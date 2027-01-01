//! The engine daemon (`neo-toolrunner --engine`): runs the external harnesses (Claude Code, Codex,
//! Kimi, Copilot, OpenCode: coding-agent CLIs with their own tool loop) as processes of a uid of
//! their own (`neo-engine`), never the server's.
//!
//! Why: a harness runs its own tools, outside Neo' approvals and sandbox. Under the server's uid it
//! reads everything the server reads (the vault, the database, every session). Here it only reaches
//! what the engine uid reaches: its own `HOME`, the private workspace of the session, and the folders
//! the daemon itself declares read-write (`--root`, roots file, same format as the tool daemon's).
//!
//! The protocol is a pipe, one run per connection: `EngineStart`, then `EngineLine` frames (one stdout
//! line each, never interpreted), then `EngineExited`. The connection closing, or `EngineStop`, stops
//! the run: `SIGTERM` to the process group, `stop_grace`, then `cgroup.kill`, and the wait until the
//! cgroup is empty. A run has its own sub-cgroup (memory, pids), a wall-clock limit, and nothing but
//! `PATH`, `LANG`, `HOME`, `TMPDIR` and the variables of the request in its environment.
//!
//! The program is a bare name looked up in the daemon's own directories (`--engine-path`, then the
//! system ones): the server cannot make the daemon run an arbitrary path. The working folder is
//! resolved HERE from names the daemon knows; a symlink leaving the root is refused.
//!
//! Without a usable delegated cgroup nothing starts (`engine_cgroup_failed`);
//! [`Confinement::UnconfinedForTests`] is for the portable tests and never chosen by the binary.

use std::collections::{BTreeMap, VecDeque};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Component, Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::roots::{RootMode, RootSpec};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use super::cgroup::{Cgroup, CgroupLimits};
use super::mcp::{
    child_setup, kill_rest, lock, pump_stderr, read_line_bounded, signal_group, valid_env_name,
    CgGuard, Confinement, Line, DRAIN_MAX, EXITED_SEND_MAX, KILL_WAIT, MCP_LANG, MCP_PATH,
    OUT_QUEUE,
};
use super::server::{call_id_of, clamp, error, refuse, send, Out};
use crate::wire::{
    encode, read_frame, EngineCwd, EngineLimits, FrameError, Request, Response, MAX_FRAME,
    MCP_MAX_MESSAGE_BYTES, MCP_STDERR_TAIL,
};

/// Runs alive at once, by default (`--max-live`): one `claude` weighs hundreds of MB.
pub const ENGINE_MAX_LIVE: usize = 1;
pub const ENGINE_STOP_GRACE: Duration = Duration::from_secs(5);

const MAX_ARGS: usize = 64;
const MAX_ARG_BYTES: usize = 64 * 1024;
const MAX_ENV: usize = 64;
const MAX_ENV_VALUE: usize = 32 * 1024;
const MAX_STDIN: usize = 4 * 1024 * 1024;
const MEMORY_MIN: u64 = 64 * 1024 * 1024;
const MEMORY_MAX: u64 = 8 * 1024 * 1024 * 1024;
const TASKS_MAX: u32 = 4096;
const TIMEOUT_MAX: u32 = 7200;

#[derive(Debug, Clone)]
pub struct EngineOptions {
    /// The daemon's state directory: `home` (the harnesses' `HOME`) and `workspaces/<session>` in it.
    pub state_dir: PathBuf,
    pub max_live: usize,
    pub stop_grace: Duration,
    /// Directories searched for the program, before the system ones.
    pub path_dirs: Vec<PathBuf>,
    /// The daemon's own folders, served `rw` or `ro` (`ro` ones are refused as a working folder:
    /// a process cannot be kept from writing without a mount namespace).
    pub roots: Vec<RootSpec>,
}

impl EngineOptions {
    pub fn new(state_dir: impl Into<PathBuf>) -> EngineOptions {
        EngineOptions {
            state_dir: state_dir.into(),
            max_live: ENGINE_MAX_LIVE,
            stop_grace: ENGINE_STOP_GRACE,
            path_dirs: Vec::new(),
            roots: Vec::new(),
        }
    }
}

pub struct EngineDaemon {
    opts: EngineOptions,
    home: PathBuf,
    workspaces: PathBuf,
    confinement: Confinement,
    seq: AtomicU64,
}

/// `[A-Za-z0-9_-]{1,64}`: a session id as a directory name.
fn valid_session_key(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A bare program name: no separator, no dot-only name.
fn valid_program(p: &str) -> bool {
    (1..=128).contains(&p.len())
        && !p.starts_with('.')
        && p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+'))
}

struct Prepared {
    run: String,
    program: PathBuf,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    cwd: PathBuf,
    stdin: Option<String>,
    limits: EngineLimits,
}

impl EngineDaemon {
    /// Prepares `<state>/home` and `<state>/workspaces` (0700).
    pub fn new(opts: EngineOptions, confinement: Confinement) -> Result<EngineDaemon, String> {
        std::fs::create_dir_all(&opts.state_dir)
            .map_err(|e| format!("cannot create the engine state directory: {e}"))?;
        let state = std::fs::canonicalize(&opts.state_dir)
            .map_err(|e| format!("cannot resolve the engine state directory: {e}"))?;
        let home = state.join("home");
        let workspaces = state.join("workspaces");
        for d in [&home, &workspaces] {
            super::mcp::private_dir(d)
                .map_err(|e| format!("cannot prepare {}: {e}", d.display()))?;
        }
        Ok(EngineDaemon {
            opts: EngineOptions {
                state_dir: state,
                ..opts
            },
            home,
            workspaces,
            confinement,
            seq: AtomicU64::new(1),
        })
    }

    fn lookup(&self, program: &str) -> Option<PathBuf> {
        let system = MCP_PATH.split(':').map(PathBuf::from);
        self.opts
            .path_dirs
            .iter()
            .cloned()
            .chain(system)
            .map(|d| d.join(program))
            .find(|p| {
                std::fs::metadata(p)
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })
    }

    /// The working folder, resolved from names the daemon knows.
    fn resolve_cwd(&self, cwd: &EngineCwd) -> Result<PathBuf, &'static str> {
        match cwd {
            EngineCwd::Workspace { session } => {
                if !valid_session_key(session) {
                    return Err("engine_bad_cwd");
                }
                let p = self.workspaces.join(session);
                super::mcp::private_dir(&p).map_err(|_| "engine_bad_cwd")?;
                Ok(p)
            }
            EngineCwd::Root { name, rel } => {
                let root = self
                    .opts
                    .roots
                    .iter()
                    .find(|r| &r.name == name)
                    .ok_or("engine_bad_cwd")?;
                if root.mode != RootMode::Rw {
                    return Err("engine_root_readonly");
                }
                let base = std::fs::canonicalize(&root.path).map_err(|_| "engine_bad_cwd")?;
                let mut p = base.clone();
                for c in Path::new(rel).components() {
                    match c {
                        Component::Normal(n) => p.push(n),
                        Component::CurDir => {}
                        _ => return Err("engine_bad_cwd"),
                    }
                }
                // A symlink that leaves the root is refused (the canonical path must stay under it).
                let real = std::fs::canonicalize(&p).map_err(|_| "engine_bad_cwd")?;
                if !real.starts_with(&base) || !real.is_dir() {
                    return Err("engine_bad_cwd");
                }
                Ok(real)
            }
        }
    }

    fn prepare(&self, r: StartArgs) -> Result<Prepared, &'static str> {
        const BAD: &str = "engine_bad_request";
        if !super::mcp::valid_server_name(&r.run)
            || r.args.len() > MAX_ARGS
            || r.args
                .iter()
                .any(|a| a.len() > MAX_ARG_BYTES || a.contains('\0'))
            || r.env.len() > MAX_ENV
            || r.env
                .iter()
                .any(|(k, v)| !valid_env_name(k) || v.len() > MAX_ENV_VALUE || v.contains('\0'))
            || r.stdin.as_ref().is_some_and(|s| s.len() > MAX_STDIN)
            || !(MEMORY_MIN..=MEMORY_MAX).contains(&r.limits.memory_max_bytes)
            || !(1..=TASKS_MAX).contains(&r.limits.tasks_max)
            || !(1..=TIMEOUT_MAX).contains(&r.limits.timeout_secs)
            || !(0..=19).contains(&r.limits.nice)
        {
            return Err(BAD);
        }
        if !valid_program(&r.program) {
            return Err(BAD);
        }
        let program = self.lookup(&r.program).ok_or("engine_unknown_program")?;
        let cwd = self.resolve_cwd(&r.cwd)?;
        Ok(Prepared {
            run: r.run,
            program,
            args: r.args,
            env: r.env,
            cwd,
            stdin: r.stdin,
            limits: r.limits,
        })
    }

    async fn spawn(
        &self,
        p: &Prepared,
    ) -> Result<(tokio::process::Child, Option<Arc<Cgroup>>), &'static str> {
        let cgroup = match &self.confinement {
            Confinement::None => return Err("engine_cgroup_failed"),
            Confinement::UnconfinedForTests => None,
            Confinement::Cgroups(d) => {
                let d = d.clone();
                let name = format!("e{}", self.seq.fetch_add(1, Ordering::Relaxed));
                let limits = CgroupLimits {
                    memory_max: p.limits.memory_max_bytes,
                    pids_max: u64::from(p.limits.tasks_max),
                    cpu_percent: 100,
                };
                match tokio::task::spawn_blocking(move || d.create_mcp(&name, &limits))
                    .await
                    .map_err(|_| "engine_cgroup_failed")?
                {
                    Ok(cg) => Some(Arc::new(cg)),
                    Err(e) => {
                        eprintln!("neo-toolrunner: cannot create the cgroup of an engine run: {e}");
                        return Err("engine_cgroup_failed");
                    }
                }
            }
        };
        let guard = CgGuard(cgroup);
        let tmp = self.home.join("tmp");
        if super::mcp::private_dir(&tmp).is_err() {
            return Err("engine_spawn_failed");
        }
        let procs = match &guard.0 {
            Some(cg) => Some(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(cg.procs_file())
                    .map_err(|_| "engine_cgroup_failed")?,
            ),
            None => None,
        };
        let mut path = String::new();
        for d in &self.opts.path_dirs {
            path.push_str(&d.to_string_lossy());
            path.push(':');
        }
        path.push_str(MCP_PATH);
        let mut cmd = tokio::process::Command::new(&p.program);
        cmd.args(&p.args)
            .env_clear()
            .env("PATH", path)
            .env("LANG", MCP_LANG)
            .env("HOME", &self.home)
            .env("TMPDIR", &tmp)
            .envs(&p.env)
            .current_dir(&p.cwd)
            .stdin(if p.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let procs_fd = procs.as_ref().map(std::os::fd::AsRawFd::as_raw_fd);
        let nice = p.limits.nice;
        // SAFETY: `child_setup` and `setpriority` only make async-signal-safe system calls.
        unsafe {
            cmd.pre_exec(move || {
                child_setup(procs_fd)?;
                libc::setpriority(libc::PRIO_PROCESS, 0, nice);
                Ok(())
            });
        }
        let spawned = cmd.spawn();
        drop(cmd);
        drop(procs);
        match spawned {
            Ok(child) => Ok((child, guard.take())),
            Err(e) => {
                eprintln!("neo-toolrunner: cannot start an engine run: {e}");
                Err("engine_spawn_failed")
            }
        }
    }
}

struct StartArgs {
    run: String,
    program: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    cwd: EngineCwd,
    stdin: Option<String>,
    limits: EngineLimits,
}

/// Forwards stdout, one line one frame, until the pipe ends.
async fn pump_stdout(
    run: String,
    stdout: tokio::process::ChildStdout,
    out: Out,
    dropped: Arc<AtomicU64>,
) {
    let mut rd = BufReader::with_capacity(64 * 1024, stdout);
    let mut buf = Vec::new();
    let mut connected = true;
    loop {
        match read_line_bounded(&mut rd, &mut buf, MCP_MAX_MESSAGE_BYTES).await {
            Err(_) => return,
            Ok(Line::Eof { partial }) => {
                if partial {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
                return;
            }
            Ok(Line::TooLong) => {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
            Ok(Line::Complete) => {
                let frame = std::str::from_utf8(&buf).ok().and_then(|s| {
                    encode(&Response::EngineLine {
                        run: run.clone(),
                        line: s.to_owned(),
                    })
                    .ok()
                });
                match frame {
                    // Once the connection is gone, keep draining so the process never blocks.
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

async fn pump_stdin(mut stdin: tokio::process::ChildStdin, text: String) {
    let _ = stdin.write_all(text.as_bytes()).await;
    let _ = stdin.shutdown().await;
}

/// Runs one process until it exits, is stopped or times out; reports `EngineExited`.
async fn run_one(
    daemon: Arc<EngineDaemon>,
    prepared: Prepared,
    mut child: tokio::process::Child,
    cgroup: CgGuard,
    stop: CancellationToken,
    out: Out,
) {
    let run = prepared.run.clone();
    let pgid = child.id().and_then(|p| i32::try_from(p).ok());
    let dropped = Arc::new(AtomicU64::new(0));
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    if let (Some(text), Some(s)) = (prepared.stdin, child.stdin.take()) {
        tokio::spawn(pump_stdin(s, text));
    }
    let mut stdout_task = child
        .stdout
        .take()
        .map(|s| tokio::spawn(pump_stdout(run.clone(), s, out.clone(), dropped.clone())));
    let mut stderr_task = child
        .stderr
        .take()
        .map(|s| tokio::spawn(pump_stderr(s, tail.clone())));

    let deadline = tokio::time::sleep(Duration::from_secs(u64::from(prepared.limits.timeout_secs)));
    tokio::pin!(deadline);
    let mut timed_out = false;
    let grace = daemon.opts.stop_grace;
    let status: Option<ExitStatus> = tokio::select! {
        s = child.wait() => s.ok(),
        () = stop.cancelled() => stop_child(&mut child, &cgroup, pgid, grace).await,
        () = &mut deadline => {
            timed_out = true;
            stop_child(&mut child, &cgroup, pgid, grace).await
        }
    };
    kill_rest(cgroup.0.as_ref(), pgid).await;
    for t in [&mut stdout_task, &mut stderr_task].into_iter().flatten() {
        if tokio::time::timeout(DRAIN_MAX, &mut *t).await.is_err() {
            t.abort();
        }
    }
    if let Some(cg) = cgroup.take() {
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(e) = cg.remove() {
                eprintln!("neo-toolrunner: cannot remove the cgroup of an engine run: {e}");
            }
        })
        .await;
    }
    let (code, signal) = match status {
        Some(s) => (s.code(), s.signal()),
        None => (None, None),
    };
    let stderr_tail = {
        let t: Vec<u8> = lock(&tail).iter().copied().collect();
        let skip = t.iter().take(3).take_while(|c| **c & 0xC0 == 0x80).count();
        String::from_utf8_lossy(&t[skip..]).into_owned()
    };
    debug_assert!(stderr_tail.len() <= MCP_STDERR_TAIL * 4);
    let dropped = dropped.load(Ordering::Relaxed);
    eprintln!(
        "neo-toolrunner: engine run `{run}` exited (code {code:?}, signal {signal:?}, \
         timed_out {timed_out}, {dropped} stdout lines dropped)"
    );
    let exited = Response::EngineExited {
        run,
        code,
        signal,
        stderr_tail,
        dropped_lines: dropped,
        timed_out,
    };
    let _ = tokio::time::timeout(EXITED_SEND_MAX, send(&out, &exited)).await;
}

async fn stop_child(
    child: &mut tokio::process::Child,
    cgroup: &CgGuard,
    pgid: Option<i32>,
    grace: Duration,
) -> Option<ExitStatus> {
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

/// Accepts connections forever; at most `max_live` at once, the next one is told `busy_connection`.
/// Only `peer_uid` may connect when given (`--peer-uid`, `SO_PEERCRED`).
pub async fn serve_engine_for(
    listener: UnixListener,
    daemon: Arc<EngineDaemon>,
    peer_uid: Option<u32>,
) {
    let slots = Arc::new(Semaphore::new(daemon.opts.max_live.max(1)));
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
        match slots.clone().try_acquire_owned() {
            Ok(permit) => {
                let daemon = daemon.clone();
                tokio::spawn(handle(stream, daemon, permit));
            }
            Err(_) => {
                tokio::spawn(refuse(stream));
            }
        }
    }
}

fn engine_error(run: String, code: &str) -> Response {
    Response::EngineError {
        run: clamp(run, 64).0,
        code: code.to_string(),
    }
}

/// The slot (`permit`) is a run's: it is freed as soon as the process is gone, whether or not the
/// client has closed its connection yet.
async fn handle(stream: UnixStream, daemon: Arc<EngineDaemon>, permit: OwnedSemaphorePermit) {
    let mut permit = Some(permit);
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
    let stop = CancellationToken::new();
    let mut started: Option<tokio::task::JoinHandle<()>> = None;

    loop {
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
            Request::EngineStart {
                run,
                program,
                args,
                env,
                cwd,
                stdin,
                limits,
            } => {
                if started.is_some() {
                    send(&out, &engine_error(run, "engine_exists")).await;
                    continue;
                }
                let name = run.clone();
                let prepared = match daemon.prepare(StartArgs {
                    run,
                    program,
                    args,
                    env,
                    cwd,
                    stdin,
                    limits,
                }) {
                    Ok(p) => p,
                    Err(code) => {
                        send(&out, &engine_error(name, code)).await;
                        continue;
                    }
                };
                match daemon.spawn(&prepared).await {
                    Ok((child, cg)) => {
                        eprintln!(
                            "neo-toolrunner: engine run `{}` started ({})",
                            prepared.run,
                            prepared.program.display()
                        );
                        send(&out, &Response::EngineStarted { run: name }).await;
                        let slot = permit.take();
                        let (d, st, o) = (daemon.clone(), stop.clone(), out.clone());
                        started = Some(tokio::spawn(async move {
                            run_one(d, prepared, child, CgGuard(cg), st, o).await;
                            drop(slot);
                        }));
                    }
                    Err(code) => send(&out, &engine_error(name, code)).await,
                }
            }
            Request::EngineStop { .. } => stop.cancel(),
            // Role: tools and MCP servers run in their own daemons, never here.
            Request::Exec { call_id, .. }
            | Request::Cancel { call_id }
            | Request::CallbackResult { call_id, .. } => {
                send(&out, &error(&clamp(call_id, 256).0, "role_refused")).await;
            }
            Request::WorkspaceDrop { .. } | Request::NetProbe { .. } => {
                send(&out, &error("", "role_refused")).await;
            }
            Request::McpStart { server, .. }
            | Request::McpSend { server, .. }
            | Request::McpStop { server } => {
                send(&out, &engine_error(server, "role_refused")).await;
            }
        }
    }
    // The connection is over: the run stops, and its slot is only freed once it is gone.
    stop.cancel();
    if let Some(t) = started {
        let _ = t.await;
    }
    drop(out);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
}
